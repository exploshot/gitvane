import re
import unittest
from pathlib import Path

from ts_source import method_body


ROOT = Path(__file__).resolve().parents[2]
EXPECTED_DAEMON_BUILDERS = {'daemonBuild', 'daemonMacosBuild'}
EXPECTED_DAEMON_DISPATCHES = {'daemon-build', 'daemon-macos-build'}
EXPECTED_MUSL_TARGETS = {'x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl'}
DEV_PINS_ARGUMENT = '$(if $(DAEMON_DEV_GUEST_PINS),--dev-guest-pins="$(DAEMON_DEV_GUEST_PINS)")'
DEV_PINS_BRANCH = re.compile(
    r'const builder = \(devGuestPins === undefined \? base : base\s*'
    r'\.withMountedFile\(DAEMON_DEV_GUEST_PINS_PATH, devGuestPins\)\s*'
    r'\.withEnvVariable\(DEV_GUEST_IMAGE_PINS_VARIABLE, DAEMON_DEV_GUEST_PINS_PATH\)\s*'
    r'\.with\(container => DAEMON_DEV_PROFILE_OVERRIDES\.reduce\('
)


class DaemonDevGuestPinsTests(unittest.TestCase):
    def test_daemon_builders_mount_dev_pins_only_for_dev_profile(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        builders = re.findall(r'^  async (daemon[A-Za-z]*Build)\(', source, re.MULTILINE)
        self.assertGreater(len(builders), 0)
        self.assertEqual(len(builders), len(set(builders)))
        self.assertEqual(set(builders), EXPECTED_DAEMON_BUILDERS)
        for name in builders:
            with self.subTest(builder=name):
                signature = re.search(rf'^  async {name}\([^\n]+\): Promise<Directory> \{{', source, re.MULTILINE)
                self.assertIsNotNone(signature)
                self.assertIn('devGuestPins?: File', signature.group())
                self.assertIn('devGuestPins)', method_body(source, name, follow=False))
                body = method_body(source, name)
                self.assertEqual(body.count('.withMountedFile(DAEMON_DEV_GUEST_PINS_PATH, devGuestPins)'), 1)
                self.assertEqual(body.count('.withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, DAEMON_DEV_GUEST_PINS_PATH)'), 1)
                self.assertRegex(body, DEV_PINS_BRANCH)
                self.assertIn('const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE', body)
                self.assertIn('const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT', body)
                self.assertIn("'--profile', profile", body)

    def test_linux_dev_profile_copies_the_binary_for_both_musl_targets(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        platforms = re.search(r'^const MUSL_PLATFORMS: [^=]+= \{([^\n]+)\}$', source, re.MULTILINE)
        self.assertIsNotNone(platforms)
        constants = dict(re.findall(r"^const (MUSL_TARGET_\w+) = '([^']+)'$", source, re.MULTILINE))
        keys = re.findall(r'\[(MUSL_TARGET_\w+)\]', platforms.group(1))
        self.assertGreater(len(keys), 0)
        self.assertEqual({constants[key] for key in keys}, EXPECTED_MUSL_TARGETS)
        self.assertIn('this.muslPlatform(target)', method_body(source, 'daemonBuildBody'))
        body = method_body(source, 'daemonBuild')
        self.assertIn('const base = cross ? this.muslCrossContainer(nativeBuilder, nativeTarget, target) : nativeBuilder', body)
        self.assertIn('const buildOutput = `${CARGO_TARGET_PATH}/${target}/${output}`', body)
        self.assertIn('`${buildOutput}/${DAEMON_BINARY}`', body)
        self.assertIn('.withFile(DAEMON_EXPECTED_GUEST_PINS_PATH, devGuestPins === undefined ? source.file(DAEMON_RELEASE_GUEST_PINS_SOURCE) : devGuestPins)', body)
        self.assertIn("'/probe.json', DAEMON_EXPECTED_GUEST_PINS_PATH", body)

    def test_make_dispatch_passes_optional_file_to_both_daemon_builders(self):
        makefile = (ROOT / 'Makefile').read_text()
        recipe = makefile.split('.PHONY: build-daemon\n', 1)[1].split('\n.PHONY:', 1)[0]
        dispatches = re.findall(r'^\s+\$\(DAGGER_RUN\) (daemon(?:-macos)?-build) [^\n]+', recipe, re.MULTILINE)
        self.assertGreater(len(dispatches), 0)
        self.assertEqual(len(dispatches), len(set(dispatches)))
        self.assertEqual(set(dispatches), EXPECTED_DAEMON_DISPATCHES)
        for dispatch in dispatches:
            with self.subTest(dispatch=dispatch):
                line = next(line for line in recipe.splitlines() if f'$(DAGGER_RUN) {dispatch} ' in line)
                self.assertIn(DEV_PINS_ARGUMENT, line)
        self.assertNotIn('DAEMON_DEV_GUEST_PINS requires DAEMON_TARGET=', recipe)


if __name__ == '__main__':
    unittest.main()
