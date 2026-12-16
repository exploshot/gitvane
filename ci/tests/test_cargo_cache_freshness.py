import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import unittest

INPUTS = (
    'Cargo.toml',
    'ci/src/index.ts',
    'crates/**',
    'tools/ci/cargo_cache_freshness.py',
    'tools/ci/cargo_snapshot.py',
)


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / 'tools/ci/cargo_cache_freshness.py'
SNAPSHOT_SCRIPT = ROOT / 'tools/ci/cargo_snapshot.py'
CI_SOURCE = ROOT / 'ci/src/index.ts'
MIN_CACHE_BUILDERS = 3
CACHE_BUILDER_METHODS = (
    'muslContainer',
    'rustToolchainContainer',
    'macosClippy',
    'gpuiMacosReleaseBinaryBody',
)
DERIVED_CACHE_BUILDER_METHODS = ('daemonBuildBody', 'daemonMacosBuildBody')
CRATES = ('alpha', 'beta')
MANIFEST = '.gitvane-cargo-content-v3.json'
FAKE_CARGO = '''#!/usr/bin/env python3
import json
import os
from pathlib import Path
import sys

root = Path.cwd()
target = root / 'target'
manifest = target / os.environ['NGG_TEST_MANIFEST']
if sys.argv[1] == 'metadata':
    packages = [
        {'id': crate, 'name': crate, 'version': '1.0.0', 'source': None,
         'manifest_path': str(root / 'crates' / crate / 'Cargo.toml')}
        for crate in ('alpha', 'beta')
    ]
    print(json.dumps({'workspace_members': ['alpha', 'beta'], 'packages': packages}))
    sys.exit(0)
if sys.argv[1] == 'clean':
    for crate in ('alpha', 'beta'):
        (target / f'{crate}.artifact').unlink(missing_ok=True)
    sys.exit(0)
(target / 'manifest-during-build').write_text(manifest.read_text() if manifest.exists() else '')
if sys.argv[1] != 'build':
    sys.exit(2)
rebuilt = []
selected = ('alpha', 'beta')
if '-p' in sys.argv:
    selected = (sys.argv[sys.argv.index('-p') + 1],)
for crate in selected:
    source = root / 'crates' / crate / 'src/lib.rs'
    artifact = target / f'{crate}.artifact'
    input_mtime = source.stat().st_mtime_ns
    if os.environ.get('NGG_TEST_WATCH_DIRECTORY') == crate:
        input_mtime = max(input_mtime, source.parent.stat().st_mtime_ns,
                          (source.parent.parent / 'Cargo.toml').stat().st_mtime_ns)
    if not artifact.exists() or input_mtime > artifact.stat().st_mtime_ns:
        artifact.write_text(source.read_text())
        rebuilt.append(crate)
with (target / 'builds.jsonl').open('a') as output:
    output.write(json.dumps(rebuilt) + '\\n')
if (target / 'fail-build').exists():
    sys.exit(3)
'''


class CargoCacheFreshnessTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        (self.root / 'Cargo.toml').write_text('[workspace]\nmembers = []\n')
        self.target = self.root / 'target'
        self.target.mkdir()
        self.sources = {}
        for crate in CRATES:
            source = self.root / 'crates' / crate / 'src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text(f'{crate} A')
            (source.parent.parent / 'Cargo.toml').write_text(f'[package]\nname = "{crate}"\n')
            self.sources[crate] = source
        self.cargo = self.root / 'fake-cargo'
        self.cargo.write_text(FAKE_CARGO)
        self.cargo.chmod(0o755)
        self.environment = dict(os.environ, NGG_CARGO_CACHE_TARGET=str(self.target),
                                NGG_TEST_MANIFEST=MANIFEST)

    def build(self, *arguments, succeeds=True):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), 'run', str(self.cargo), 'build',
             *(arguments or ('--workspace',))],
            cwd=self.root, env=self.environment, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode == 0, succeeds, result.stderr)
        return json.loads((self.target / 'builds.jsonl').read_text().splitlines()[-1]) if succeeds else None

    def test_older_source_content_rebuilds_only_its_crate(self):
        self.assertEqual(self.build(), list(CRATES))
        self.assertEqual(self.build(), [])
        changed = self.sources['alpha']
        changed.write_text('alpha B')
        os.utime(changed, (1, 1))
        self.assertLess(changed.stat().st_mtime_ns,
                        (self.target / 'alpha.artifact').stat().st_mtime_ns)
        self.assertEqual(self.build(), ['alpha'])
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha B')
        self.assertEqual((self.target / 'beta.artifact').read_text(), 'beta A')
        self.assertEqual(self.build(), [])
        changed.write_text('alpha A')
        os.utime(changed, (1, 1))
        self.assertEqual(self.build(), ['alpha'])
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha A')
        manifest = json.loads((self.target / MANIFEST).read_text())
        self.assertEqual(manifest['files']['crates/alpha/src/lib.rs']['digest'],
                         hashlib.sha256(b'alpha A').hexdigest())

    def test_newer_unchanged_source_mtime_reuses_cache(self):
        self.build()
        source = self.sources['alpha']
        artifact = self.target / 'alpha.artifact'
        touched = artifact.stat().st_mtime_ns + 1
        os.utime(source, ns=(touched, touched))
        self.assertEqual(self.build(), [])

    def test_failed_build_restores_prior_content_after_partial_compile(self):
        self.build()
        manifest = self.target / MANIFEST
        self.sources['alpha'].write_text('alpha B')
        os.utime(self.sources['alpha'], (1, 1))
        (self.target / 'fail-build').touch()
        self.build(succeeds=False)
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha B')
        during = json.loads((self.target / 'manifest-during-build').read_text())
        self.assertEqual(during['files']['crates/alpha/src/lib.rs']['digest'],
                         hashlib.sha256(b'alpha B').hexdigest())
        self.assertEqual(json.loads(manifest.read_text()), during)
        (self.target / 'fail-build').unlink()
        self.sources['alpha'].write_text('alpha A')
        os.utime(self.sources['alpha'], (1, 1))
        self.assertEqual(self.build(), ['alpha'])
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha A')
        recorded = json.loads(manifest.read_text())
        self.assertEqual(recorded['files']['crates/alpha/src/lib.rs']['digest'],
                         hashlib.sha256(b'alpha A').hexdigest())

    def test_package_build_restores_unbuilt_crate_epoch(self):
        self.build()
        self.sources['beta'].write_text('beta B')
        os.utime(self.sources['beta'], (1, 1))
        self.assertEqual(self.build('-p', 'alpha'), [])
        self.assertEqual((self.target / 'beta.artifact').read_text(), 'beta A')
        os.utime(self.sources['beta'], (1, 1))
        self.assertEqual(self.build(), ['beta'])
        self.assertEqual((self.target / 'beta.artifact').read_text(), 'beta B')

    def test_newer_deletion_preserves_directory_and_manifest_stamps(self):
        self.environment['NGG_TEST_WATCH_DIRECTORY'] = 'alpha'
        directory = self.sources['alpha'].parent
        manifest = directory.parent / 'Cargo.toml'
        first = directory / 'a.txt'
        older = directory / 'z.txt'
        first.write_text('a')
        older.write_text('z')
        self.assertEqual(self.build(), list(CRATES))
        older.unlink()
        self.assertEqual(self.build(), ['alpha'])
        first.unlink()
        self.assertEqual(self.build(), ['alpha'])
        entries = json.loads((self.target / MANIFEST).read_text())['files']
        first_stamp = entries['crates/alpha/src/a.txt']['stamp']
        older_stamp = entries['crates/alpha/src/z.txt']['stamp']
        self.assertGreater(first_stamp, older_stamp)
        self.assertEqual(directory.stat().st_mtime_ns, first_stamp)
        self.assertEqual(manifest.stat().st_mtime_ns, first_stamp)
        self.assertEqual(self.build(), [])

    def test_installed_cargo_command_runs_content_check(self):
        binary = self.root / 'bin'
        binary.mkdir()
        rustup = binary / 'rustup'
        rustup.write_text(f'#!/bin/sh\nprintf "%s\\n" {shlex.quote(str(self.cargo))}\n')
        rustup.chmod(0o755)
        cargo = binary / 'cargo'
        cargo.write_text('#!/bin/sh\nexit 2\n')
        cargo.chmod(0o755)
        environment = dict(self.environment, PATH=str(binary) + os.pathsep + os.environ['PATH'])
        install = subprocess.run([sys.executable, str(SCRIPT), 'install'], cwd=self.root,
                                 env=environment, capture_output=True, text=True)
        self.assertEqual(install.returncode, 0, install.stderr)
        built = subprocess.run([str(cargo), 'build', '--workspace'], cwd=self.root,
                               env=environment, capture_output=True, text=True)
        self.assertEqual(built.returncode, 0, built.stderr)
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha A')
        self.assertTrue((self.target / MANIFEST).is_file())

    def test_snapshot_preserves_freshness_after_direct_cargo_build(self):
        binary = self.root / 'bin'
        binary.mkdir()
        rustup = binary / 'rustup'
        rustup.write_text(f'#!/bin/sh\nprintf "%s\\n" {shlex.quote(str(self.cargo))}\n')
        rustup.chmod(0o755)
        cargo = binary / 'cargo'
        cargo.write_text('#!/bin/sh\nexit 2\n')
        cargo.chmod(0o755)
        environment = dict(self.environment, PATH=str(binary) + os.pathsep + os.environ['PATH'],
                           CARGO_HOME=str(self.root / 'cargo-home'))
        install = subprocess.run([sys.executable, str(SCRIPT), 'install'], cwd=self.root,
                                 env=environment, capture_output=True, text=True)
        self.assertEqual(install.returncode, 0, install.stderr)

        def snapshot():
            result = subprocess.run([sys.executable, str(SNAPSHOT_SCRIPT), 'build', '--workspace'],
                                    cwd=self.root, env=environment, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            events = [json.loads(line.removeprefix('cargo snapshot: '))
                      for line in result.stderr.splitlines()
                      if line.startswith('cargo snapshot: {')]
            stabilized = [event for event in events if event['event'] == 'mtimes_stabilized']
            self.assertEqual(len(stabilized), 1)
            return stabilized[0]

        snapshot()
        self.sources['alpha'].write_text('alpha B')
        os.utime(self.sources['alpha'], (1, 1))
        direct = subprocess.run([str(cargo), 'build', '--workspace'], cwd=self.root,
                                env=environment, capture_output=True, text=True)
        self.assertEqual(direct.returncode, 0, direct.stderr)
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha B')
        self.sources['alpha'].write_text('alpha A')
        os.utime(self.sources['alpha'], (1, 1))
        self.assertGreaterEqual(snapshot()['restamped'], 1)
        self.assertEqual((self.target / 'alpha.artifact').read_text(), 'alpha A')
        self.assertEqual((self.target / 'beta.artifact').read_text(), 'beta A')
        builds = [json.loads(line) for line in (self.target / 'builds.jsonl').read_text().splitlines()]
        self.assertGreaterEqual(len(builds), 5)
        self.assertEqual(builds[-2:], [['alpha'], []])

    def test_every_target_cache_mount_uses_shared_builder(self):
        source = CI_SOURCE.read_text()
        mounts = re.findall(r'\.withMountedCache\(CARGO_TARGET_PATH,', source)
        builders = re.findall(r'this\.withCargoTargetCache\(', source)
        self.assertGreaterEqual(len(builders), MIN_CACHE_BUILDERS)
        self.assertEqual(
            len(builders), len(CACHE_BUILDER_METHODS) + len(DERIVED_CACHE_BUILDER_METHODS))
        self.assertEqual(len(mounts), 1)
        self.assertIn(".withExec(['python3', CARGO_CONTENT_FRESHNESS, 'install'])", source)
        self.assertIn("const CARGO_CONTENT_FRESHNESS = '/src/tools/ci/cargo_cache_freshness.py'", source)
        methods = list(re.finditer(r'^  private (?:async )?(\w+)\(', source, re.MULTILINE))
        for name in CACHE_BUILDER_METHODS:
            with self.subTest(builder=name):
                matches = [(index, match) for index, match in enumerate(methods)
                           if match.group(1) == name]
                self.assertEqual(len(matches), 1)
                index, match = matches[0]
                end = methods[index + 1].start() if index + 1 < len(methods) else len(source)
                body = source[match.start():end]
                container = re.search(r'const container =', body)
                mount = re.search(r"\.with(?:Mounted)?Directory\('/src',", body)
                builder = re.search(r'this\.withCargoTargetCache\(container,', body)
                self.assertIsNotNone(container)
                self.assertIsNotNone(mount)
                self.assertIsNotNone(builder)
                self.assertLess(container.start(), mount.start())
                self.assertLess(mount.start(), builder.start())
        for name in DERIVED_CACHE_BUILDER_METHODS:
            with self.subTest(derived=name):
                matches = [(index, match) for index, match in enumerate(methods)
                           if match.group(1) == name]
                self.assertEqual(len(matches), 1)
                index, match = matches[0]
                end = methods[index + 1].start() if index + 1 < len(methods) else len(source)
                self.assertEqual(source[match.start():end].count('this.withCargoTargetCache('), 1)


if __name__ == '__main__':
    unittest.main()
