import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo_snapshot.py'
FAKE_CARGO = '''#!/usr/bin/env python3
import json, os, pathlib, sys
root = pathlib.Path.cwd()
args = sys.argv[1:]
with (root / 'calls.jsonl').open('a') as log:
    log.write(json.dumps(args) + '\\n')
if args[0] == 'metadata':
    if os.environ.get('FAIL_METADATA'):
        sys.exit(2)
    print(json.dumps({'workspace_members': ['app', 'shared-types'], 'packages': [
        {'id': 'app', 'name': 'app', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'src-tauri' / 'Cargo.toml')},
        {'id': 'shared-types', 'name': 'shared-types', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'crates' / 'shared-types' / 'Cargo.toml')} ,
        {'id': 'vendor', 'name': 'vendor', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'vendor' / 'fixture' / 'Cargo.toml')},
        {'name': 'registry-dependency', 'version': '1.0.0', 'source': 'registry+fixture'},
    ]}))
elif args[0] == 'clean':
    tag = root / 'target' / 'CACHEDIR.TAG'
    if not tag.is_file() or not tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'):
        sys.exit(101)
    (root / 'target' / 'artifact').unlink(missing_ok=True)
else:
    (root / 'target' / 'artifact').write_text((root / 'crates' / 'shared-types' / 'lib.rs').read_text())
    if os.environ.get('FAIL_BUILD'):
        sys.exit(3)
'''


class CargoSnapshotTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'Cargo.toml').write_text('[workspace]\nmembers = []\n')
        source = self.root / 'crates' / 'shared-types'
        source.mkdir(parents=True)
        (source / 'Cargo.toml').write_text('[package]')
        (self.root / 'src-tauri').mkdir()
        (self.root / 'src-tauri' / 'Cargo.toml').write_text('[package]')
        vendor = self.root / 'vendor' / 'fixture'
        vendor.mkdir(parents=True)
        (vendor / 'Cargo.toml').write_text('[package]')
        self.vendor = vendor / 'lib.rs'
        self.vendor.write_text('vendor version A')
        self.source = source / 'lib.rs'
        self.source.write_text('version A')
        binary = self.root / 'bin'
        binary.mkdir()
        cargo = binary / 'cargo'
        cargo.write_text(FAKE_CARGO)
        cargo.chmod(0o755)
        self.env = dict(os.environ, PATH=str(binary) + os.pathsep + os.environ['PATH'])
        self.env.pop('CARGO_TARGET_DIR', None)
        self.env['NGG_CARGO_CACHE_TARGET'] = str(self.root / 'target')

    def run_cargo(self, succeeds=True, **environment):
        result = subprocess.run([sys.executable, str(SCRIPT), 'check', '--workspace'], cwd=self.root,
                                env=dict(self.env, **environment), capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, succeeds, result.stderr)
        return self.calls()

    def calls(self):
        calls = [json.loads(line) for line in (self.root / 'calls.jsonl').read_text().splitlines()]
        self.assertGreaterEqual(len(calls), 1)
        return calls

    def clean_count(self):
        return sum(call[0] == 'clean' for call in self.calls())

    def test_older_mtime_source_changes_and_reverts_invalidate_shared_contracts(self):
        self.run_cargo()
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo()
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version B')
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')

    def test_unchanged_content_reuses_cache_and_registry_dependencies_are_retained(self):
        self.run_cargo()
        os.utime(self.source, None)
        calls = self.run_cargo()
        self.assertEqual(self.clean_count(), 1)
        clean = next(call for call in calls if call[0] == 'clean')
        self.assertIn('app@1.0.0', clean)
        self.assertIn('shared-types@1.0.0', clean)
        self.assertNotIn('registry-dependency@1.0.0', clean)

    def test_failed_build_has_no_success_marker_and_retry_cleans_partial_artifacts(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.assertFalse((self.root / 'target' / '.gitvane-source-v1').exists())
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)

    def test_failed_new_snapshot_then_revert_cannot_reuse_old_success_marker(self):
        self.run_cargo()
        self.source.write_text('version B')
        self.run_cargo(succeeds=False, FAIL_BUILD='1')
        self.source.write_text('version A')
        self.run_cargo()
        self.assertEqual(self.clean_count(), 3)
        self.assertEqual((self.root / 'target' / 'artifact').read_text(), 'version A')

    def test_metadata_failure_does_not_compile_or_mark_success(self):
        calls = self.run_cargo(succeeds=False, FAIL_METADATA='1')
        self.assertEqual([call[0] for call in calls], ['metadata'])
        self.assertFalse((self.root / 'target' / '.gitvane-source-v1').exists())

    def test_every_dagger_rust_compilation_uses_the_same_exec_wrapper(self):
        index = SCRIPT.parents[2] / 'ci' / 'src' / 'index.ts'
        source = index.read_text()
        commands = ['check', 'test', 'run', 'clippy']
        count = sum(source.count(f"...CARGO_SNAPSHOT, '{command}'") for command in commands)
        self.assertGreaterEqual(count, 9)
        for command in commands:
            self.assertNotIn(f".withExec(['cargo', '{command}'", source)
        self.assertIn("'tools/ci/**'", source)

    def test_workspace_change_retains_vendor_artifacts_but_vendor_change_invalidates_them(self):
        self.run_cargo()
        self.source.write_text('version B')
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean), 2)
        self.assertIn('vendor@1.0.0', clean[0])
        self.assertNotIn('vendor@1.0.0', clean[1])
        self.vendor.write_text('vendor version B')
        os.utime(self.vendor, (1, 1))
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean']
        self.assertEqual(len(clean), 3)
        self.assertIn('vendor@1.0.0', clean[2])

    def test_missing_tag_is_initialized_only_for_the_owned_workspace_mount(self):
        self.run_cargo()
        tag = self.root / 'target' / 'CACHEDIR.TAG'
        self.assertTrue(tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'))

    def test_invalid_existing_tag_is_preserved_and_no_cargo_command_runs(self):
        target = self.root / 'target'
        target.mkdir()
        tag = target / 'CACHEDIR.TAG'
        tag.write_text('unrelated cache tag')
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(tag.read_text(), 'unrelated cache tag')
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_unrelated_custom_target_is_not_tagged_even_with_an_ownership_override(self):
        target = self.root / 'unrelated'
        environment = dict(self.env, CARGO_TARGET_DIR=str(target), NGG_CARGO_CACHE_TARGET=str(target))
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=environment, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(target.exists())
        self.assertFalse((self.root / 'calls.jsonl').exists())

    def test_symlink_cache_tag_is_refused_without_modifying_its_target(self):
        target = self.root / 'target'
        target.mkdir()
        protected = self.root / 'protected'
        protected.write_text('unrelated file')
        (target / 'CACHEDIR.TAG').symlink_to(protected)
        result = subprocess.run([sys.executable, str(SCRIPT), 'check'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(protected.read_text(), 'unrelated file')
        self.assertFalse((self.root / 'calls.jsonl').exists())
