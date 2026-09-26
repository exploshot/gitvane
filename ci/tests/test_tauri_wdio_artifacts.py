from pathlib import Path
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]


class TauriWdioArtifactTests(unittest.TestCase):
    def test_optional_webdriver_dependency_is_locked(self):
        workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())
        app = tomllib.loads((ROOT / 'src-tauri/Cargo.toml').read_text())
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
        name = 'tauri-plugin-wdio-webdriver'
        version = workspace['workspace']['dependencies'][name].removeprefix('=')
        packages = [package for package in lock['package'] if package['name'] == name]
        self.assertEqual(len(packages), 1)
        self.assertEqual(packages[0]['version'], version)
        self.assertIn('checksum', packages[0])
        self.assertIn(name, app['dependencies'])
        self.assertIn(name, next(package for package in lock['package']
                                 if package['name'] == app['package']['name'])['dependencies'])

    def test_macos_command_uses_workspace_target_directory(self):
        readme = (ROOT / 'tools/tauri-wdio/README.md').read_text()
        commands = re.findall(r'^GITVANE_E2E_APP_BINARY="([^"]+)" node run\.mjs$',
                              readme, re.MULTILINE)
        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0], '$(git rev-parse --show-toplevel)/target/debug/ngg')


if __name__ == '__main__':
    unittest.main()
