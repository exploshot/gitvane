import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo_snapshot.py'
sys.path.insert(0, str(SCRIPT.parent))
from cargo_cache_freshness import ACTIVE_ENV  # noqa: E402
MARKER = '.gitvane-source-v2'
# NGG-265
RECOVERY_JOURNAL = '.gitvane-recovery-v1'
OLD_TIME = 1
COMMAND_TIMEOUT = 120
APP = 'fn main() { fixture_vendor::noop(); let dto = fixture_dto::value(); println!("{}:{}", dto.version, dto.number); }\n'
DTO = '''pub struct Contract {{ pub version: &'static str, pub number: u32 }}
pub fn value() -> Contract {{ Contract {{ version: env!("FIXTURE_BUILD_VERSION"), number: {number} }} }}
'''


class RealCargoSnapshotTests(unittest.TestCase):
    def setUp(self):
        self.assertEqual(os.environ.get('NGG_CARGO_REAL_ACCEPTANCE'), '1',
                         'Run only through make test-cargo-snapshot / Dagger')
        self.assertTrue(os.environ.get('NGG_CARGO_REAL_RUN_ID'), 'Fresh run ID required')
        self.temp = tempfile.TemporaryDirectory(prefix='gitvane-cargo-real-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.env = dict(os.environ)
        self.env.pop('CARGO_BUILD_TARGET', None)
        self.env['CARGO_TARGET_DIR'] = str(self.root / 'target')
        self.env['NGG_CARGO_CACHE_TARGET'] = str(self.root / 'target')
        self.env['CARGO_NET_OFFLINE'] = 'true'
        self.env['CARGO_INCREMENTAL'] = '0'
        self.env.pop('RUSTC_WRAPPER', None)
        self.env.pop('RUSTC_WORKSPACE_WRAPPER', None)
        version = self.command(['rustc', '-vV']).stdout
        hosts = [line.removeprefix('host: ') for line in version.splitlines()
                 if line.startswith('host: ')]
        self.assertEqual(len(hosts), 1, version)
        self.host = hosts[0]
        (self.root / 'Cargo.toml').write_text(
            '[workspace]\nresolver = "2"\nmembers = ["crates/dto", "crates/app"]\n'
            'exclude = ["vendor/fixture-vendor"]\n')
        dto = self.root / 'crates' / 'dto'
        app = self.root / 'crates' / 'app'
        vendor = self.root / 'vendor' / 'fixture-vendor'
        for path in (dto, app, vendor):
            (path / 'src').mkdir(parents=True)
        (vendor / 'Cargo.toml').write_text(
            '[package]\nname = "fixture-vendor"\nversion = "0.1.0"\nedition = "2021"\n')
        (vendor / 'src' / 'lib.rs').write_text('pub fn noop() {}\n')
        os.utime(vendor / 'src' / 'lib.rs', (OLD_TIME, OLD_TIME))
        (dto / 'Cargo.toml').write_text(
            '[package]\nname = "fixture-dto"\nversion = "0.1.0"\nedition = "2024"\n')
        (app / 'Cargo.toml').write_text(
            '[package]\nname = "fixture-app"\nversion = "0.1.0"\nedition = "2024"\n'
            '[dependencies]\nfixture-dto = { path = "../dto" }\n'
            'fixture-vendor = { path = "../../vendor/fixture-vendor" }\n')
        self.build_script = dto / 'build.rs'
        self.dto = dto / 'src' / 'lib.rs'
        self.app = app / 'src' / 'main.rs'
        self.app.write_text(APP)
        self.edit('A', 11)
        self.command(['cargo', 'generate-lockfile', '--offline'])
        metadata = json.loads(self.command([
            'cargo', 'metadata', '--locked', '--offline', '--format-version', '1',
        ]).stdout)
        vendor_packages = [package for package in metadata['packages']
                           if package['name'] == 'fixture-vendor']
        self.assertEqual(len(vendor_packages), 1)
        self.assertIsNone(vendor_packages[0]['source'])
        self.assertNotIn(vendor_packages[0]['id'], metadata['workspace_members'],
                         'Vendored path dependency must remain outside the workspace')
        self.selectors = [(False, False), (True, False), (False, True), (True, True)]
        self.assertEqual(len(set(self.selectors)), 4)

    def command(self, arguments, success=True, env=None):
        result = subprocess.run(arguments, cwd=self.root, env=env or self.env,
                                capture_output=True, text=True, timeout=COMMAND_TIMEOUT)
        self.assertEqual(result.returncode == 0, success,
                         f'{arguments!r}\n{result.stdout}\n{result.stderr}')
        return result

    def edit(self, version, number):
        self.build_script.write_text(
            'fn main() { println!("cargo:rustc-env=FIXTURE_BUILD_VERSION=' + version + '"); }\n')
        os.utime(self.build_script, (OLD_TIME, OLD_TIME))
        self.dto.write_text(DTO.format(version=version, number=number))
        os.utime(self.dto, (OLD_TIME, OLD_TIME))

    def build(self, selector, guarded=True, success=True):
        explicit, release = selector
        arguments = ['build', '--locked', '--offline', '--workspace']
        if explicit:
            arguments.extend(['--target', self.host])
        if release:
            arguments.append('--release')
        prefix = [sys.executable, str(SCRIPT)] if guarded else ['cargo']
        env = self.env if guarded else dict(self.env, **{ACTIVE_ENV: '1'})
        return self.command(prefix + arguments, success, env)

    def vendor_artifacts(self, selector):
        explicit, release = selector
        directory = self.root / 'target'
        if explicit:
            directory /= self.host
        deps = directory / ('release' if release else 'debug') / 'deps'
        if not deps.is_dir():
            return []
        return sorted(deps.glob('libfixture_vendor-*.rlib'))

    def output(self, selector):
        explicit, release = selector
        directory = self.root / 'target'
        if explicit:
            directory /= self.host
        binary = directory / ('release' if release else 'debug') / 'fixture-app'
        self.assertTrue(binary.is_file(), str(binary))
        return self.command([str(binary)]).stdout.strip()

    def test_unguarded_old_mtime_control_reproduces_stale_dto_output(self):
        observed = []
        for selector in self.selectors:
            self.build(selector, guarded=False)
            observed.append(self.output(selector))
        self.assertEqual(observed, ['A:11'] * 4)
        self.edit('B', 22)
        self.assertEqual(self.dto.read_text(), DTO.format(version='B', number=22))
        stale = []
        for selector in self.selectors:
            self.build(selector, guarded=False)
            stale.append(self.output(selector))
        self.assertEqual(stale, ['A:11'] * 4,
                         'Control must reproduce Cargo mtime staleness to discriminate')

    def test_returning_to_historical_scope_cleans_shared_host_build_script(self):
        scopes = [(False, False), (True, False)]
        baseline = []
        for selector in scopes:
            self.build(selector)
            baseline.append(self.output(selector))
        self.assertEqual(baseline, ['A:11', 'A:11'])
        self.edit('B', 22)
        self.build(scopes[0])
        self.assertEqual(self.output(scopes[0]), 'B:22')
        recorded = json.loads((self.root / 'target' / MARKER).read_text())
        self.assertEqual(len(recorded['scopes']), 1, 'Old source scopes must lose authority')
        self.edit('A', 11)
        self.build(scopes[1])
        self.assertEqual(self.output(scopes[1]), 'A:11')
        reverted = json.loads((self.root / 'target' / MARKER).read_text())
        self.assertEqual(len(reverted['scopes']), 1)
        self.assertNotEqual(next(iter(recorded['scopes'].values()))['source'],
                            next(iter(reverted['scopes'].values()))['source'])
        self.build(scopes[0])
        self.assertEqual(self.output(scopes[0]), 'A:11')

    def test_real_target_profiles_revert_and_failed_build_never_publish_stale_dto(self):
        seen = []
        for selector in self.selectors:
            self.build(selector)
            seen.append(self.output(selector))
        self.assertEqual(seen, ['A:11'] * 4)
        self.edit('B', 22)
        changed = []
        order = [self.selectors[1], self.selectors[2], self.selectors[3], self.selectors[0]]
        self.assertEqual(len(set(order)), 4)
        for selector in order:
            self.build(selector)
            changed.append(self.output(selector))
        self.assertEqual(changed, ['B:22'] * 4)
        self.edit('A', 11)
        reverted = []
        for selector in reversed(order):
            self.build(selector)
            reverted.append(self.output(selector))
        self.assertEqual(reverted, ['A:11'] * 4)
        self.edit('B', 22)
        self.app.write_text('compile_error!("fixture compile failure");\n' + APP)
        os.utime(self.app, (OLD_TIME, OLD_TIME))
        failed = self.build((True, True), success=False)
        self.assertIn('fixture compile failure', failed.stderr)
        self.assertFalse((self.root / 'target' / MARKER).exists())
        self.assertTrue((self.root / 'target' / RECOVERY_JOURNAL).exists())
        self.app.write_text(APP)
        os.utime(self.app, (OLD_TIME, OLD_TIME))
        self.edit('A', 11)
        recovered = []
        for selector in self.selectors:
            self.build(selector)
            recovered.append(self.output(selector))
        self.assertEqual(recovered, ['A:11'] * 4)
        self.assertTrue((self.root / 'target' / MARKER).is_file())
        self.assertFalse((self.root / 'target' / RECOVERY_JOURNAL).exists())

    # NGG-265
    def test_failed_run_retry_keeps_unchanged_vendor_while_shared_rebuilds(self):
        selector = (False, False)
        self.build(selector)
        self.assertEqual(self.output(selector), 'A:11')
        vendor_rlibs = self.vendor_artifacts(selector)
        self.assertEqual(len(vendor_rlibs), 1, 'Vendor rlib must exist after initial build')
        vendor_rlib = vendor_rlibs[0]
        mtime_before = os.stat(vendor_rlib).st_mtime_ns

        self.edit('B', 22)
        self.app.write_text('compile_error!("intentional failure");\n' + APP)
        os.utime(self.app, (OLD_TIME, OLD_TIME))
        failed = self.build(selector, success=False)
        self.assertIn('intentional failure', failed.stderr)
        self.assertFalse((self.root / 'target' / MARKER).exists())
        self.assertTrue((self.root / 'target' / RECOVERY_JOURNAL).exists())
        self.assertTrue(vendor_rlib.is_file(), 'Failed build must retain unchanged vendor rlib')

        self.app.write_text(APP)
        os.utime(self.app, (OLD_TIME, OLD_TIME))
        self.build(selector)
        self.assertEqual(self.output(selector), 'B:22', 'Shared artifacts must rebuild to new version')
        self.assertTrue(vendor_rlib.is_file())
        mtime_after = os.stat(vendor_rlib).st_mtime_ns
        self.assertEqual(mtime_before, mtime_after, 'Unchanged vendor artifact was retained and not recompiled')
        self.assertTrue((self.root / 'target' / MARKER).is_file())
        self.assertFalse((self.root / 'target' / RECOVERY_JOURNAL).exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
