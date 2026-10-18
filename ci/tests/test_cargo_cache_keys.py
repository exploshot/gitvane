from pathlib import Path
import re
import tomllib
import unittest


SOURCE = Path(__file__).resolve().parents[1] / 'src/index.ts'
TOOLCHAIN = Path(__file__).resolve().parents[2] / 'rust-toolchain.toml'


class CargoCacheKeyTests(unittest.TestCase):
    def test_gate_target_keys_are_stable_and_isolated(self):
        source = SOURCE.read_text()
        expected = {
            'CARGO_TARGET_VOLUME': 'default',
            'CARGO_SHARDED_TEST_VOLUME': 'sharded-tests-snapshot-v1',
            'CARGO_GENERATED_TYPES_VOLUME': 'generated-types',
            'CARGO_TAURI_MCP_VOLUME': 'tauri-mcp',
        }
        actual = dict(re.findall(
            r'^const (CARGO_\w+_VOLUME) = `\$\{CARGO_CACHE_PREFIX\}-([^`]+)`$',
            source,
            re.MULTILINE,
        ))
        self.assertGreater(len(actual), 0)
        self.assertEqual(actual, expected)
        self.assertEqual(len(set(actual.values())), len(actual))
        channel = tomllib.loads(TOOLCHAIN.read_text())['toolchain']['channel']
        self.assertIn(f"const RUST_TOOLCHAIN = '{channel}'", source)
        self.assertIn('const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`', source)
        self.assertIn("const CARGO_CACHE_PREFIX = `ngg-cargo-target-rust-${RUST_TOOLCHAIN.replaceAll('.', '-')}`", source)

    def test_installed_toolchain_matches_manifest_before_cargo(self):
        source = SOURCE.read_text()
        toolchain = tomllib.loads(TOOLCHAIN.read_text())['toolchain']
        bodies = re.findall(r'private withInstalledToolchain\(.*?\n  \}', source, re.DOTALL)
        self.assertEqual(len(bodies), 1)
        body = bodies[0]
        self.assertIn(".withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)", body)
        components = re.search(r"\.withExec\(\['rustup', 'component', 'add', '--toolchain', RUST_TOOLCHAIN, ([^\]]+)\]\)", body)
        self.assertIsNotNone(components)
        actual = re.findall(r"'([^']+)'", components.group(1))
        self.assertGreater(len(actual), 0)
        self.assertEqual(actual, toolchain['components'])
        self.assertLess(body.index(".withEnvVariable('RUSTUP_TOOLCHAIN'"), body.index(".withExec(['rustup', 'component'"))
        self.assertLess(body.index(".withExec(['rustup', 'component'"), body.index(".withExec(['cargo', '--version'])"))

    def test_run_values_never_enter_cache_volume_keys(self):
        source = SOURCE.read_text()
        mounts = re.findall(r'dag\.cacheVolume\(([^)]*)\)', source)
        self.assertGreaterEqual(len(mounts), 10)
        for mount in mounts:
            self.assertNotRegex(mount, r'runId|Date\.now|Math\.random|sourceDigest|LANE_CACHE_BUST')
        self.assertIn('cacheVolume === CARGO_SHARDED_TEST_VOLUME ? { sharing: CacheSharingMode.Locked } : {}', source)
        self.assertIn('.withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(cacheVolume), options)', source)
        self.assertIn('this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME))', source)
        self.assertIn('this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)))', source)
        self.assertIn('CARGO_GENERATED_TYPES_VOLUME)', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_TEST_CACHE}`', source)
        self.assertIn('`${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}`', source)


if __name__ == '__main__':
    unittest.main()
