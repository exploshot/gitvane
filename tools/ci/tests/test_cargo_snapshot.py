import ast
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo_snapshot.py'
REPO_ROOT = SCRIPT.parents[2]
FAKE_CARGO = '''#!/usr/bin/env python3
import json, os, pathlib, sys
root = pathlib.Path.cwd()
args = sys.argv[1:]
options = args[1:args.index('--')] if '--' in args else args[1:]
def option(name, default=None):
    if name in options:
        return options[options.index(name) + 1]
    for argument in options:
        if argument.startswith(name + '='):
            return argument.split('=', 1)[1]
    return default
profile = option('--profile', 'release' if '--release' in options or '-r' in options or args[0] == 'bench' else 'dev')
triple = option('--target', os.environ.get('CARGO_BUILD_TARGET'))
artifact = root / 'target'
if triple:
    artifact = artifact / triple
if profile != 'dev':
    artifact = artifact / profile
artifact = artifact / 'artifact'
with (root / 'calls.jsonl').open('a') as log:
    log.write(json.dumps(args) + '\\n')
if args[0] == 'metadata':
    if os.environ.get('FAIL_METADATA'):
        sys.exit(2)
    workspace_members = ['app', 'shared-types']
    packages = [
        {'id': 'app', 'name': 'app', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'src-tauri' / 'Cargo.toml')},
        {'id': 'shared-types', 'name': 'shared-types', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'crates' / 'shared-types' / 'Cargo.toml')} ,
        {'id': 'vendor', 'name': 'vendor', 'version': '1.0.0', 'source': None, 'manifest_path': str(root / 'vendor' / 'fixture' / 'Cargo.toml')},
        {'name': 'registry-dependency', 'version': '1.0.0', 'source': 'registry+fixture'},
    ]
    dropped = os.environ.get('DROP_PACKAGE')
    if dropped:
        workspace_members = [member for member in workspace_members if member != dropped]
        packages = [package for package in packages if package.get('id') != dropped]
    print(json.dumps({'workspace_members': workspace_members, 'packages': packages}))
elif args[0] == 'clean':
    tag = root / 'target' / 'CACHEDIR.TAG'
    if not tag.is_file() or not tag.read_bytes().startswith(b'Signature: 8a477f597d28d172789f06886806bc55'):
        sys.exit(101)
    artifact.unlink(missing_ok=True)
else:
    artifact.parent.mkdir(parents=True, exist_ok=True)
    if not artifact.exists():
        artifact.write_text((root / 'crates' / 'shared-types' / 'lib.rs').read_text())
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
        self.env.pop('CARGO_BUILD_TARGET', None)
        self.env['CARGO_HOME'] = str(self.root / 'cargo-home')
        self.env['NGG_CARGO_CACHE_TARGET'] = str(self.root / 'target')

    def run_cargo(self, succeeds=True, arguments=None, **environment):
        if arguments is None:
            arguments = ['check', '--workspace']
        result = subprocess.run([sys.executable, str(SCRIPT), *arguments], cwd=self.root,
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
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())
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

    def test_toolchain_only_change_invalidates_workspace_members_but_not_vendor(self):
        toolchain = self.root / 'rust-toolchain.toml'
        toolchain.write_text('[toolchain]\nchannel = "1.98.0"\n')
        self.run_cargo()
        toolchain.write_text('[toolchain]\nchannel = "1.99.0"\n')
        calls = self.run_cargo()
        clean = [call for call in calls if call[0] == 'clean'][-1]
        self.assertIn('app@1.0.0', clean)
        self.assertIn('shared-types@1.0.0', clean)
        self.assertNotIn('vendor@1.0.0', clean)
        self.assertNotIn('registry-dependency@1.0.0', clean)

    def test_metadata_failure_does_not_compile_or_mark_success(self):
        calls = self.run_cargo(succeeds=False, FAIL_METADATA='1')
        self.assertEqual([call[0] for call in calls], ['metadata'])
        self.assertFalse((self.root / 'target' / '.gitvane-source-v2').exists())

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

    def test_unchanged_workspace_member_is_not_cleaned_when_a_sibling_changes(self):
        self.run_cargo()
        self.source.write_text('version B')
        calls = self.run_cargo()
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertGreaterEqual(len(clean_calls), 1)
        clean = clean_calls[-1]
        self.assertIn('shared-types@1.0.0', clean)
        self.assertNotIn('app@1.0.0', clean)

    def test_package_removed_from_the_workspace_drops_its_recorded_digest(self):
        self.run_cargo()
        marker = json.loads((self.root / 'target' / '.gitvane-source-v2').read_text())
        scope = next(iter(marker['scopes']))
        self.assertIn('app@1.0.0', marker['scopes'][scope]['packages'])
        self.source.write_text('version B')
        calls = self.run_cargo(DROP_PACKAGE='app')
        clean_calls = [call for call in calls if call[0] == 'clean']
        self.assertGreaterEqual(len(clean_calls), 1)
        clean = clean_calls[-1]
        self.assertNotIn('app@1.0.0', clean)
        self.assertIn('shared-types@1.0.0', clean)
        marker = json.loads((self.root / 'target' / '.gitvane-source-v2').read_text())
        self.assertNotIn('app@1.0.0', marker['scopes'][scope]['packages'])
        self.assertIn('shared-types@1.0.0', marker['scopes'][scope]['packages'])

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


    def test_clean_forwards_target_and_profile_selection_before_package_specs(self):
        cases = [
            (['build', '--target', 'aarch64-unknown-linux-musl', '--release'],
             ['--profile', 'release', '--target', 'aarch64-unknown-linux-musl']),
            (['test', '--target=x86_64-unknown-linux-musl', '-r'],
             ['--profile', 'release', '--target', 'x86_64-unknown-linux-musl']),
            (['build', '--profile=fast', '--target', 'aarch64-unknown-linux-musl'],
             ['--profile', 'fast', '--target', 'aarch64-unknown-linux-musl']),
            (['check', '--profile', 'custom'], ['--profile', 'custom']),
            (['bench'], ['--profile', 'release']),
            (['test', '--', '--target', 'not-a-build-target', '--release'], ['--profile', 'dev']),
        ]
        self.assertEqual(len(cases), 6)
        for index, (arguments, selectors) in enumerate(cases):
            self.source.write_text(f'case {index}')
            calls = self.run_cargo(arguments=arguments)
            clean = [call for call in calls if call[0] == 'clean'][-1]
            self.assertEqual(clean[:3], ['clean', '--target-dir', str(self.root / 'target')])
            self.assertEqual(clean[3:3 + len(selectors)], selectors)
            self.assertIn('shared-types@1.0.0', clean)
            self.assertNotIn('registry-dependency@1.0.0', clean)
            self.assertEqual(calls[-1], arguments)
        self.assertEqual(self.clean_count(), 6)

    def test_source_changes_invalidate_each_populated_target_profile_scope(self):
        release = ['build', '--target', 'aarch64-unknown-linux-musl', '--release']
        debug = ['check', '--workspace']
        self.run_cargo(arguments=release)
        self.run_cargo(arguments=debug)
        release_artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        debug_artifact = self.root / 'target/artifact'
        self.assertEqual(release_artifact.read_text(), 'version A')
        self.assertEqual(debug_artifact.read_text(), 'version A')
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=debug)
        self.assertEqual(debug_artifact.read_text(), 'version B')
        self.assertEqual(release_artifact.read_text(), 'version A')
        self.run_cargo(arguments=release)
        self.assertEqual(release_artifact.read_text(), 'version B')
        self.assertEqual(self.clean_count(), 4)
        self.run_cargo(arguments=release)
        self.run_cargo(arguments=debug)
        self.assertEqual(self.clean_count(), 4)

    def test_repeated_targets_and_environment_target_get_distinct_scopes(self):
        arguments = ['build', '--release', '--target', 'aarch64-unknown-linux-musl',
                     '--target=x86_64-unknown-linux-musl']
        calls = self.run_cargo(arguments=arguments)
        clean = [call for call in calls if call[0] == 'clean'][-1]
        self.assertEqual(clean.count('--target'), 2)
        self.assertIn('aarch64-unknown-linux-musl', clean)
        self.assertIn('x86_64-unknown-linux-musl', clean)
        for triple in ['aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl']:
            self.run_cargo(CARGO_BUILD_TARGET=triple)
            self.assertEqual((self.root / 'target' / triple / 'artifact').read_text(), 'version A')
        self.assertEqual(self.clean_count(), 3)

    def test_legacy_global_marker_cannot_authorize_target_profile_cache(self):
        artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        artifact.parent.mkdir(parents=True)
        artifact.write_text('stale normalized timestamp artifact')
        (self.root / 'target/.gitvane-source-v1').write_text(json.dumps({'source': 'legacy', 'packages': {}}))
        self.run_cargo(arguments=['build', '--release', '--target=aarch64-unknown-linux-musl'])
        self.assertEqual(artifact.read_text(), 'version A')
        self.assertEqual(self.clean_count(), 1)
        self.assertTrue((self.root / 'target/.gitvane-source-v2').is_file())
        self.assertFalse((self.root / 'target/.gitvane-source-v1').exists())

    def test_invalid_selector_or_target_override_runs_no_cargo(self):
        cases = [['build', '--target'], ['test', '--profile='],
                 ['build', '--release', '--profile', 'fast'],
                 ['build', '--target-dir', '/outside-owned-cache'],
                 ['build', '--config', 'build.target="x86_64-unknown-linux-musl"'],
                 ['+stable', 'build']]
        self.assertEqual(len(cases), 6)
        for arguments in cases:
            result = subprocess.run([sys.executable, str(SCRIPT), *arguments], cwd=self.root,
                                    env=self.env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_changed_cargo_target_configuration_invalidates_the_scope(self):
        configuration = self.root / '.cargo'
        configuration.mkdir()
        path = configuration / 'config.toml'
        for triple in ['aarch64-unknown-linux-musl', 'x86_64-unknown-linux-musl']:
            path.write_text(f'[build]\ntarget = "{triple}"\n')
            self.run_cargo()
        self.assertEqual(self.clean_count(), 2)
        self.run_cargo()
        self.assertEqual(self.clean_count(), 2)

    def test_cargo_configuration_cannot_redirect_the_owned_target_directory(self):
        configuration = self.root / '.cargo'
        configuration.mkdir()
        (configuration / 'config.toml').write_text('[build]\ntarget-dir = "/unowned"\n')
        result = subprocess.run([sys.executable, str(SCRIPT), 'build'], cwd=self.root,
                                env=self.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_equivalent_target_profile_spellings_reuse_the_same_scope(self):
        cases = [
            ['build', '--target', 'aarch64-unknown-linux-musl', '--release'],
            ['test', '--target=aarch64-unknown-linux-musl', '-r'],
            ['build', '--profile=release', '--target', 'aarch64-unknown-linux-musl'],
        ]
        self.assertEqual(len(cases), 3)
        for arguments in cases:
            self.run_cargo(arguments=arguments)
        self.assertEqual(self.clean_count(), 1)

    def test_environment_cannot_redirect_intermediate_or_target_directories(self):
        variables = ['CARGO_BUILD_TARGET_DIR', 'CARGO_BUILD_BUILD_DIR', 'CARGO_BUILD_DIR']
        self.assertEqual(len(variables), 3)
        for variable in variables:
            result = subprocess.run([sys.executable, str(SCRIPT), 'build'], cwd=self.root,
                                    env=dict(self.env, **{variable: '/unowned'}), capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((self.root / 'calls.jsonl').exists())


    def test_reverting_after_an_overlapping_selection_cannot_reuse_its_old_marker(self):
        single = ['build', '--release', '--target', 'aarch64-unknown-linux-musl']
        overlap = [*single, '--target', 'x86_64-unknown-linux-musl']
        self.run_cargo(arguments=single)
        artifact = self.root / 'target/aarch64-unknown-linux-musl/release/artifact'
        self.assertEqual(artifact.read_text(), 'version A')
        self.source.write_text('version B')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=overlap)
        self.assertEqual(artifact.read_text(), 'version B')
        self.source.write_text('version A')
        os.utime(self.source, (1, 1))
        self.run_cargo(arguments=single)
        self.assertEqual(artifact.read_text(), 'version A')
        self.assertEqual(self.clean_count(), 3)


class SourceRootsCoverWorkspaceMembers(unittest.TestCase):
    def source_roots(self):
        text = SCRIPT.read_text()
        match = re.search(r'SOURCE_ROOTS = (\(.*?\))', text, re.DOTALL)
        self.assertIsNotNone(match, 'SOURCE_ROOTS literal not found in cargo_snapshot.py')
        roots = ast.literal_eval(match.group(1))
        self.assertGreater(len(roots), 0)
        return roots

    def workspace_members(self):
        manifest = tomllib.loads((REPO_ROOT / 'Cargo.toml').read_text())
        members = manifest['workspace']['members']
        self.assertGreater(len(members), 0)
        expanded = []
        for member in members:
            matches = sorted(REPO_ROOT.glob(member)) if '*' in member else [REPO_ROOT / member]
            expanded.extend(path.relative_to(REPO_ROOT).as_posix() for path in matches)
        self.assertGreater(len(expanded), 0)
        return expanded

    def test_every_workspace_member_is_covered_by_a_source_root(self):
        members = self.workspace_members()
        roots = self.source_roots()
        for member in members:
            covered = any(member == root or member.startswith(root + '/') for root in roots)
            self.assertTrue(covered, member)
