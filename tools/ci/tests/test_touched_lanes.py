import importlib.util
import re
import tomllib
from pathlib import Path
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]

spec = importlib.util.spec_from_file_location('touched_lanes', ROOT / 'tools/ci/touched_lanes.py')
touched_lanes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(touched_lanes)


class TouchedLanesSpecTests(unittest.TestCase):
    def spec(self, required):
        def git(command, *_arguments):
            return {'merge-base': 'merge-base-sha', 'rev-parse': 'head-sha'}[command]

        with mock.patch.object(touched_lanes, 'git', side_effect=git) as commands, \
                mock.patch.object(touched_lanes, 'requirements', return_value=required) as derive:
            result = touched_lanes.spec('origin/main', 'HEAD')
        commands.assert_any_call('merge-base', 'origin/main', 'HEAD')
        derive.assert_called_once_with('merge-base-sha', 'head-sha')
        return result

    def test_the_spec_lists_each_package_with_comma_joined_targets(self):
        self.assertEqual(self.spec({'store': ['lib', 'cache'], 'agents': ['lease']}),
                         'store:lib,cache agents:lease')

    def test_named_packages_get_their_targets_and_an_unknown_name_fails(self):
        files = {'crates/store/Cargo.toml', 'crates/store/src/lib.rs'}
        with mock.patch.object(touched_lanes, 'lane_files', return_value=files), \
                mock.patch.object(touched_lanes, 'git', return_value='[package]\nname = "store"\n'):
            self.assertEqual(touched_lanes.package_requirements('HEAD', ['store']), {'store': ['lib']})
            with self.assertRaisesRegex(LookupError, 'absent is not a package'):
                touched_lanes.package_requirements('HEAD', ['absent'])

    def test_everything_that_goes_into_the_webview_build_touches_its_lane(self):
        files = {'crates/webview-wpe/Cargo.toml', 'crates/webview-wpe/Cargo.lock',
                 'crates/webview-wire/Cargo.toml', 'crates/shared-errors/Cargo.toml',
                 'crates/store/Cargo.toml'}
        manifests = {
            'base:Cargo.toml': '[workspace.dependencies]\nserde = "1"',
            'head:Cargo.toml': '[workspace.dependencies]\nserde = "2"',
        }
        member = '[dependencies]\nserde = { workspace = true }'
        cases = {
            'nix/webview-wpe.nix': {'crates/webview-wpe'},
            'nix/wpewebkit.nix': {'crates/webview-wpe'},
            'crates/webview-wpe/build.rs': {'crates/webview-wpe'},
            'crates/webview-wpe/Cargo.lock': {'crates/webview-wpe'},
            'crates/webview-wire/src/limits.rs': {'crates/webview-wpe', 'crates/webview-wire'},
            'crates/shared-errors/src/code.rs': {'crates/shared-errors'},
            'crates/shared-errors/src/webview_wire.rs': {'crates/webview-wpe', 'crates/shared-errors'},
            'Cargo.toml': {'crates/webview-wpe'},
            'rustfmt.toml': {'crates/webview-wpe'},
            'rust-toolchain.toml': {'crates/webview-wpe'},
            'crates/store/build.rs': set(),
        }
        for path, touched in cases.items():
            def git(command, *arguments):
                if command == 'show':
                    return manifests.get(arguments[0], member)
                return path + '\0'

            with self.subTest(path), mock.patch.object(touched_lanes, 'git', side_effect=git):
                self.assertEqual(touched_lanes.touched_crate_directories('base', 'head', files), touched)
        nix = (ROOT / 'nix/webview-wpe.nix').read_text()
        read = {path for path in re.findall(r'\.\./([\w./-]+)', nix) if path != '.'}
        self.assertGreaterEqual(len(read), 5)
        listed = {source.rstrip('/') for source in touched_lanes.NIX_LANE_SOURCES}
        for path in read:
            with self.subTest(path):
                self.assertTrue(path in listed or path.startswith(touched_lanes.NIX_LANE_DIRECTORY))

    def test_everything_that_goes_into_the_lore_helper_touches_its_lane(self):
        lane = touched_lanes.LORE_LANE_DIRECTORY
        manifest = tomllib.loads((ROOT / lane / 'Cargo.toml').read_text())
        local = [(ROOT / lane / entry['path']).resolve().relative_to(ROOT).as_posix()
                 for entry in manifest['dependencies'].values()
                 if isinstance(entry, dict) and 'path' in entry]
        self.assertGreaterEqual(len(local), 3)
        files = {f'{path}/Cargo.toml' for path in [lane, *local]} | {f'{lane}/Cargo.lock'}
        for path in [*(f'{path}/src/lore.rs' for path in local), f'{lane}/Cargo.lock', 'deny.toml']:
            with self.subTest(path), mock.patch.object(touched_lanes, 'git', return_value=path + '\0'), \
                    mock.patch.object(touched_lanes, 'reaches_nix_lane', return_value=False):
                self.assertIn(lane, touched_lanes.touched_crate_directories('base', 'head', files))
        gate = re.search(r'LORE_LANE_TEST_TARGETS = \[(.*?),', (ROOT / 'ci/src/index.ts').read_text())
        self.assertEqual([gate.group(1).strip("'")], [entry['name'] for entry in manifest['test']])

    def test_the_webview_lane_runs_every_test_that_needs_no_vm(self):
        manifest = tomllib.loads((ROOT / 'crates/webview-wpe/Cargo.toml').read_text())
        lane = [entry['name'] for entry in manifest['test'] if 'required-features' not in entry]
        vm_only = {('webview-wpe', entry['name']) for entry in manifest['test'] if 'required-features' in entry}
        self.assertEqual(vm_only, touched_lanes.VM_ONLY_TEST_TARGETS)
        files = {'crates/webview-wpe/Cargo.toml', 'crates/webview-wpe/src/lib.rs'}
        with mock.patch.object(touched_lanes, 'registry_entries', return_value=set()):
            targets = touched_lanes.lane_package_targets('head', 'crates/webview-wpe', manifest, files)
        self.assertEqual(targets, sorted([*lane, 'lib']))
        nix = re.search(r'cargoTestExtraArgs = "(.*)";', (ROOT / 'nix/webview-wpe.nix').read_text())
        self.assertEqual(re.findall(r'--test (\w+)', nix.group(1)), lane)
        gate = re.search(r'NIX_LANE_TEST_TARGETS = \[(.*)\]', (ROOT / 'ci/src/index.ts').read_text())
        self.assertEqual(re.findall(r"'(\w+)'", gate.group(1)), lane)

    def test_a_range_touching_no_package_prints_an_empty_spec(self):
        self.assertEqual(self.spec({}), '')


if __name__ == '__main__':
    unittest.main()
