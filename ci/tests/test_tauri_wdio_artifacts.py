from pathlib import Path
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]


class TauriWdioArtifactTests(unittest.TestCase):
    def test_make_target_runs_the_lane_with_a_released_gate_lock(self):
        makefile = (ROOT / 'Makefile').read_text()
        self.assertIn('.PHONY: test-tauri-wdio\n', makefile)
        target = makefile.split('test-tauri-wdio:\n', 1)[1].split('\n\n', 1)[0]
        self.assertIn('test-tauri-wdio', makefile.split('GATED_TARGETS :=', 1)[1].split('\n', 1)[0])
        self.assertIn('$(DAGGER_RUN) tauri-wdio --source=. --run-id="$(LANE_RUN_ID)"', target)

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

    def test_automated_tauri_launchers_select_the_e2e_recents_profile(self):
        launcher = (ROOT / 'tools/tauri-wdio/run.mjs').read_text()
        self.assertIn("const E2E_PROFILE_ENV = 'GITVANE_E2E_PROFILE'", launcher)
        self.assertIn('[E2E_PROFILE_ENV]: E2E_PROFILE_ENABLED', launcher)
        ci = (ROOT / 'ci/src/index.ts').read_text()
        wdio = ci.split('async tauriWdio(', 1)[1].split('\n  @func()', 1)[0]
        self.assertIn('.withEnvVariable(TAURI_E2E_PROFILE_ENV, TAURI_E2E_PROFILE_ENABLED)', wdio)
        self.assertIn("const TAURI_E2E_PROFILE_ENV = 'GITVANE_E2E_PROFILE'", ci)
        main = (ROOT / 'src-tauri/src/main.rs').read_text()
        self.assertIn('const E2E_MCP_QA_PROFILE: bool = cfg!(feature = "mcp-bridge")', main)

    def test_preview_guest_is_self_contained_and_permission_spec_is_required(self):
        launcher = (ROOT / 'tools/tauri-wdio/run.mjs').read_text()
        guest = (ROOT / 'tools/tauri-wdio/guest-session.mjs').read_text()
        config = (ROOT / 'tools/tauri-wdio/wdio.conf.mjs').read_text()
        spec = (ROOT / 'tools/tauri-wdio/tests/preview-permissions.e2e.mjs').read_text()
        preview = (ROOT / 'src-tauri/src/preview_commands.rs').read_text()
        self.assertIn('guestSession = await startGuestSession()', launcher)
        self.assertIn('fixtureEnv.GITVANE_E2E_PREVIEW_ENDPOINT = guestSession.endpoint', launcher)
        self.assertIn("server.listen(EPHEMERAL_PORT, LOOPBACK_HOST)", guest)
        self.assertIn("const LOOPBACK_HOST = '127.0.0.1'", guest)
        self.assertIn('navigator.mediaDevices.getUserMedia({ [kind]: true })', guest)
        self.assertNotIn('ideal:', guest)
        self.assertIn("resolve('tests/preview-permissions.e2e.mjs')", config)
        self.assertNotIn('GITVANE_E2E_PREVIEW_SESSION_ID ?', config)
        self.assertIn("const PERMISSION_NAMES = ['camera', 'microphone', 'geolocation', 'notification']", spec)
        self.assertIn('assert.equal(completed.size, PERMISSION_NAMES.length)', spec)
        self.assertIn("assert.equal(reports.camera, 'NotAllowedError')", spec)
        self.assertIn("assert.equal(reports.microphone, 'NotAllowedError')", spec)
        self.assertIn("assert.equal(reports.notification, 'denied')", spec)
        self.assertNotIn("result === 'unsupported'", spec)
        self.assertIn(
            '    #[cfg(all(feature = "wdio-webdriver", debug_assertions))]\n'
            '    {\n        use webkit2gtk::{SettingsExt, WebViewExt};',
            preview,
        )
        self.assertIn('set_enable_mock_capture_devices(true)', preview)

    def test_preview_permission_spec_runs_in_linux_and_macos_native_bundle_lanes(self):
        ci = (ROOT / 'ci/src/index.ts').read_text()
        linux = ci.split('async tauriWdio(', 1)[1].split('\n  @func()', 1)[0]
        workflow = (ROOT / '.github/workflows/verify.yml').read_text()
        macos = workflow.split('  macos-preview-wdio:\n', 1)[1].split('\n  verify:', 1)[0]
        self.assertIn("['--debug', '--features', 'wdio-webdriver']", linux)
        self.assertIn('source.directory(\'tools/tauri-wdio\')', linux)
        self.assertIn(".withExec(['node', '--test', 'guest-session.test.mjs'])", linux)
        self.assertIn('xvfb-run -a node run.mjs', linux)
        self.assertIn('runs-on: macos-latest', macos)
        self.assertIn('tauri build --debug --features wdio-webdriver --bundles app', macos)
        self.assertIn('node --test tools/tauri-wdio/guest-session.test.mjs', macos)
        self.assertIn('node run.mjs', macos)

    def test_native_permission_acceptance_requires_completed_spec_receipt(self):
        launcher = (ROOT / 'tools/tauri-wdio/run.mjs').read_text()
        guest = (ROOT / 'tools/tauri-wdio/guest-session.mjs').read_text()
        spec = (ROOT / 'tools/tauri-wdio/tests/preview-permissions.e2e.mjs').read_text()
        self.assertIn('assert.equal(guestSession.permissionAcceptanceCount(), 1', launcher)
        self.assertIn("request.url === PERMISSION_ACCEPTANCE_PATH && request.method === 'POST'", guest)
        self.assertIn('assert.equal(reports.notification, \'denied\')', spec)
        self.assertLess(spec.index("assert.equal(reports.notification, 'denied')"),
                        spec.index("fetch(new URL(PERMISSION_ACCEPTANCE_PATH, endpoint), { method: 'POST' })"))

    def test_macos_preview_bundle_enables_pnpm_for_tauri_build_hook(self):
        workflow = (ROOT / '.github/workflows/verify.yml').read_text()
        macos = workflow.split('  macos-preview-wdio:\n', 1)[1].split('\n  verify:', 1)[0]
        tauri = (ROOT / 'src-tauri/tauri.conf.json').read_text()
        self.assertIn('"beforeBuildCommand": "pnpm build"', tauri)
        enable = macos.index('corepack enable pnpm')
        install = macos.index('corepack pnpm install --frozen-lockfile')
        build = macos.index('corepack pnpm tauri build --debug --features wdio-webdriver --bundles app')
        self.assertLess(enable, install)
        self.assertLess(install, build)


if __name__ == '__main__':
    unittest.main()
